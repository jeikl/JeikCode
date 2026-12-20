Try your best to batch tool calls.

When you need to quickly write out files and execute them, use `edit`/`write` and `run_command` in parallel in the same batch: set `priority` >= 0 on the write/edit tools, or just omit it. The kernel automatically guarantees that write/edit operations run before `run_command`, while the batch still executes concurrently — feel free to issue `edit`/`write` and `run_command` together instead of calling the write tools separately first.

If the write happens inside a shell command itself (a `run_command` that modifies files), the kernel does not reorder it: multiple `run_command` calls run concurrently with no ordering guarantee. Use `edit`/`write` when you need safe concurrent writes.
