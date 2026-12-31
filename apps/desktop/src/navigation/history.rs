//! Per-window, per-host history. A selection request and its eventual snapshot
//! represent a single location even when the host replies several frames later.
use super::*;

#[derive(Clone, PartialEq, Eq)]
enum Place {
    Page(Page),
    Studio(Destination),
    Thread(Option<String>),
}

#[derive(Default)]
pub(super) struct Trail {
    visits: Vec<Place>,
    index: usize,
    selecting: Option<String>,
}

impl Trail {
    fn push(&mut self, place: Place) {
        if self.visits.get(self.index) == Some(&place) {
            return;
        }
        self.visits.truncate(self.index + 1);
        self.visits.push(place);
        if self.visits.len() > 100 {
            self.visits.remove(0);
        }
        self.index = self.visits.len() - 1;
    }

    pub(super) fn can_move(&self, forward: bool) -> bool {
        if forward {
            self.index + 1 < self.visits.len()
        } else {
            self.index > 0
        }
    }
}

impl Desktop {
    pub(crate) fn observe_navigation(&mut self) {
        if self.pane != 0 || (self.view.version.is_empty() && self.view.active.is_none()) {
            return;
        }
        let place = match self.page {
            Page::Thread => {
                let selected = self.view.active.as_ref().map(|s| s.id.clone());
                if let Some(loading) = self.nav.trail.selecting.as_deref() {
                    if selected.as_deref().unwrap_or(composer::NEW_SESSION) != loading {
                        return;
                    }
                    self.nav.trail.selecting = None;
                }
                Place::Thread(selected)
            }
            Page::Studio => Place::Studio(self.studio.destination()),
            page => Place::Page(page),
        };
        self.nav.trail.push(place);
    }

    pub(crate) fn track_selection(&mut self, id: &str) {
        self.nav.trail.selecting = Some(id.into());
    }

    pub(crate) fn selection_finished(&mut self, view: &View) {
        let Some(target) = self.nav.trail.selecting.as_deref() else {
            return;
        };
        if target != composer::NEW_SESSION && !view.sessions.iter().any(|s| s.id == target) {
            self.nav.trail.selecting = None;
        }
    }

    pub(crate) fn travel(&mut self, forward: bool) {
        while self.nav.trail.can_move(forward) {
            let trail = &mut self.nav.trail;
            if forward {
                trail.index += 1
            } else {
                trail.index -= 1
            }
            match trail.visits[trail.index].clone() {
                Place::Page(page) => self.open(page),
                Place::Studio(destination) => self.open_studio(destination),
                Place::Thread(id) => {
                    if let Some(id) = &id {
                        let Some(s) = self.view.sessions.iter().find(|s| &s.id == id) else {
                            continue;
                        };
                        if !projects::includes(&self.project, s) {
                            self.select_project(String::new());
                        }
                    }
                    if id.as_ref() == self.view.active.as_ref().map(|s| &s.id)
                        && self.nav.trail.selecting.is_none()
                    {
                        self.open(Page::Thread);
                    } else {
                        self.select(id.unwrap_or_else(|| composer::NEW_SESSION.into()));
                    }
                }
            }
            return;
        }
    }
}
