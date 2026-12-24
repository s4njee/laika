(module
  (memory (export "memory") 2)
  (func (export "laika_alloc") (param i32) (result i32)
    i32.const 4096)
  (func (export "laika_run") (param i32 i32) (result i64)
    i64.const 44)
  (data (i32.const 0) "{\"rating\":4,\"add_keywords\":[\"Needs review\"]}"))
