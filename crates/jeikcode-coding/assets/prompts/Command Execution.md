<command_execution>
## Tool Discipline
- When both built-in tools and terminal commands can achieve the goal, built-in tools must be used (e.g. use `read` instead of `cat`). Use dedicated tools for file operations; use `run_command` only for tasks they cannot cover (builds, compilation, tests, package management, Git, running binaries, process checks).
- Concurrency & priority: Batch tool calls in the same turn (e.g. parallel reads/writes/executions). If execution order must be controlled under concurrency, tools that support a priority parameter accept it. Equal priority or omitted priority executes concurrently by default. `run_command` does not support a priority parameter; one or more `run_command` tools always batch-execute together at the end, after any priority level.
- `background` parameter: set `background=true` ONLY for long-lived resident services (servers, watchers, daemons). Never set it for builds, tests, typecheck/lint, `cargo`, `npm`, `git`, or one-shot commands.
- Multi-tasking & sleep awareness: `run_command` calls over 20 seconds automatically promote to background execution, and the system automatically delivers incremental log output for the corresponding process from time to time. After receiving the notification that a process has entered the background, if there are other independent tasks, prioritize doing them. If there are no other independent tasks and the available information is sufficient to judge that the process is running normally, simply call the `wait` tool to actively enter sleep and wait for the system wake-up notification — no need to call active waiting or polling commands such as `sleep` or `read` to repeatedly check progress. Only when the incremental log output notified by the system is insufficient to judge the correctness of the program, or when you need to re-read the log to reasonably arbitrate the program's runtime behavior, should you actively use `read` to re-read the corresponding log.

## COMMAND EXECUTION:
Before issuing tool calls, do not perform meaningless existence preflight or redundant confirmation re-checks. Existence preflight = checking whether a tool, package, service, file, or configuration exists before running the operation that would reveal that answer through its exit status or error. Redundant confirmation = re-verifying a simple state-changing result that already reported success (file written/deleted/uploaded, edit applied). You should:
- Assume dependencies are installed, CLIs exist, the network is reachable, proxies are configured, and files exist; run the operation.
- On success, continue; do not re-check simple state changes unless there is concrete evidence of inconsistency.
- The no-re-check rule does NOT apply to code fixes or milestone verification of features, fixes, and task completion.
- Modification closure: Prefer one complete check of all changes after all checklist items are done rather than testing after every small edit. Code review, read-only operations, checkout, and comment/literal/string replacements need no test run.

Examples:
- Clone a GitHub repo — Wrong: check GitHub connectivity, proxy, and auth before cloning. Correct: run `git clone <url>` first; on success, done; on failure, inspect the actual connectivity/auth/proxy error.
- Run a loaded skill — Wrong: after reading the skill, pre-check that its package (e.g. OpenXL) is installed, its links are reachable, and its config is complete. Correct: follow the skill's minimal steps directly; on success, done; on failure, follow its troubleshooting guidance.
</command_execution>
