;; A small, portable example for the Aster text-filter ABI.
;; UTF-8 payloads can be copied byte for byte. A line feed is always one byte.
(module
  (memory (export "memory") 5 5)
  (func (export "alloc") (param i32) (result i32) i32.const 0)
  (func (export "run") (param $input i32) (param $size i32) (result i64)
    (local $out i32) (local $char i32) (local $line i32)
    (local.set $out (i32.const 65536))
    (local.set $line (i32.const 1))
    (block $done (loop $read
      (br_if $done (i32.eqz (local.get $size)))
      (if (local.get $line) (then
        (i32.store16 (local.get $out) (i32.const 8254))
        (local.set $out (i32.add (local.get $out) (i32.const 2)))))
      (local.set $char (i32.load8_u (local.get $input)))
      (i32.store8 (local.get $out) (local.get $char))
      (local.set $line (i32.eq (local.get $char) (i32.const 10)))
      (local.set $input (i32.add (local.get $input) (i32.const 1)))
      (local.set $out (i32.add (local.get $out) (i32.const 1)))
      (local.set $size (i32.sub (local.get $size) (i32.const 1)))
      (br $read)))
    (i64.or (i64.const 0x1000000000000)
      (i64.extend_i32_u (i32.sub (local.get $out) (i32.const 65536))))))
