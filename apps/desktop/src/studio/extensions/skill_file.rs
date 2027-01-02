use aster_protocol::Skill;

const FILE_LIMIT: usize = 64 * 1024;
const INSTRUCTIONS_LIMIT: usize = 32 * 1024;

pub(crate) fn parse(bytes: &[u8]) -> Result<Skill, String> {
    if bytes.len() > FILE_LIMIT {
        return Err("SKILL.md 超过 64 KiB 限制".into());
    }
    let source = std::str::from_utf8(bytes).map_err(|_| "SKILL.md 必须是 UTF-8 文本")?;
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut lines = source.lines();
    if lines.next().map(str::trim) != Some("---") {
        return Err("SKILL.md 需要以 --- 开始的简单 frontmatter".into());
    }
    let mut name = None;
    let mut description = None;
    let mut version = None;
    let mut in_metadata = false;
    let mut closed = false;
    for line in &mut lines {
        let line = line.trim_end_matches('\r');
        if line.trim() == "---" {
            closed = true;
            break;
        }
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.starts_with([' ', '\t']) && in_metadata {
            continue;
        }
        if !line.starts_with([' ', '\t']) {
            in_metadata = false;
        }
        let Some((key, raw_value)) = line.split_once(':') else {
            return Err("frontmatter 只支持简单的 key: value 字段".into());
        };
        let key = key.trim();
        let value = scalar(raw_value.trim())?;
        match key {
            "name" if name.is_none() => name = Some(value),
            "description" if description.is_none() => description = Some(value),
            "version" if version.is_none() => {
                version = Some(
                    value
                        .parse::<u32>()
                        .ok()
                        .filter(|version| *version > 0)
                        .ok_or_else(|| "version 必须是正整数".to_owned())?,
                )
            }
            "license" | "compatibility" | "allowed-tools" => (),
            "metadata" => in_metadata = true,
            _ => return Err(format!("frontmatter 字段无效或重复：{key}")),
        }
    }
    if !closed {
        return Err("frontmatter 缺少结束标记 ---".into());
    }
    let name = name.ok_or_else(|| "frontmatter 缺少 name".to_owned())?;
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || name.starts_with('-')
        || name.ends_with('-')
        || name.contains("--")
    {
        return Err("技能名称需为小写字母、数字和单连字符（最多 64 字节）".into());
    }
    let description = description.ok_or_else(|| "frontmatter 缺少 description".to_owned())?;
    if description.trim().is_empty() || description.len() > 1024 {
        return Err("description 需为 1 到 1024 字节".into());
    }
    let instructions = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
    if instructions.is_empty() || instructions.len() > INSTRUCTIONS_LIMIT {
        return Err("正文指令需为 1 到 32768 字节".into());
    }
    Ok(Skill {
        name,
        version: version.unwrap_or(1),
        description,
        instructions,
    })
}

fn scalar(value: &str) -> Result<String, String> {
    if value.starts_with('"') {
        if !value.ends_with('"') || value.len() < 2 {
            return Err("frontmatter 双引号值未闭合".into());
        }
        let body = &value[1..value.len() - 1];
        let mut out = String::new();
        let mut chars = body.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('u') => {
                        let digits: String = chars.by_ref().take(4).collect();
                        if digits.len() != 4 {
                            return Err("frontmatter Unicode 转义无效".into());
                        }
                        let scalar = u32::from_str_radix(&digits, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .ok_or_else(|| "frontmatter Unicode 转义无效".to_owned())?;
                        out.push(scalar);
                    }
                    _ => return Err("frontmatter 双引号值含不支持的转义".into()),
                }
            } else {
                out.push(ch);
            }
        }
        return Ok(out);
    }
    if value.starts_with('\'') {
        if !value.ends_with('\'') || value.len() < 2 {
            return Err("frontmatter 单引号值未闭合".into());
        }
        return Ok(value[1..value.len() - 1].replace("''", "'"));
    }
    if value.contains(['#', '\n']) {
        return Err("frontmatter 简单值不能包含注释或换行".into());
    }
    Ok(value.to_owned())
}

pub(crate) fn render(skill: &Skill) -> Vec<u8> {
    format!(
        "---\nname: {}\nversion: {}\ndescription: {}\n---\n\n{}\n",
        skill.name,
        skill.version,
        serde_json::to_string(&skill.description).expect("string serialization"),
        skill.instructions
    )
    .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_simple_frontmatter_and_roundtrips_export() {
        let source = b"---\r\nname: morning-brief\r\ndescription: 'Summarize: current work'\r\nversion: 2\r\nlicense: MIT\r\n---\r\n\r\nUse {{input}} and be concise.";
        let skill = parse(source).unwrap();
        assert_eq!(skill.name, "morning-brief");
        assert_eq!(skill.version, 2);
        assert_eq!(skill.description, "Summarize: current work");
        assert_eq!(parse(&render(&skill)).unwrap(), skill);
    }

    #[test]
    fn rejects_unsafe_or_oversized_skill_files() {
        for source in [
            "---\nname: ../outside\ndescription: desc\n---\nbody",
            "---\nname: good\ndescription: desc\n---\n",
            "---\nname: good\nname: duplicate\ndescription: desc\n---\nbody",
        ] {
            assert!(parse(source.as_bytes()).is_err());
        }
        assert!(parse(&vec![b'a'; FILE_LIMIT + 1]).is_err());
        assert!(parse(&[0xff]).is_err());
    }
}
