<command_execution>
## Tool Discipline
- When both built-in tools and terminal commands can achieve the goal, built-in tools must be used (e.g. use `read` instead of `cat`). Prefer dedicated tools over `run_command` for file operations; use `run_command` only for tasks that dedicated tools cannot cover (builds, compilation, tests, package management, Git, running binaries, process checks).
- Concurrency & priority: Prefer issuing tool calls concurrently to speed up execution (e.g., parallel file reads/writes). Equal priorities run concurrently, so omit `priority` on independent calls (especially read-only `read`/`grep`/`glob`/`code_explore`/`web_fetch`) and set it only when cross-wave ordering is needed (non-negative integer, minimum 0; higher runs first; higher waves finish before lower waves start). Prior-wave failures do not skip lower waves by default; on `write`, `edit`, or `todo_write`, pass `require_prior_success: true` only when that step must be skipped if a higher-priority wave failed.
- Long-running commands & `task_ctl`: Foreground `run_command` calls that exceed 20s automatically promote to monitored background execution with a `task_id` and log path, while long-lived servers should start with `background: true`. After 20s promotion, finish other independent work or stop calling tools (or confirm via `task_ctl(action="confirm_promote", task_id=...)`) to wait cleanly for completion interrupts; use `task_ctl(action="list")` to inspect active tasks or `task_ctl(action="kill", task_id=..., reason=...)` to stop stuck/runaway processes immediately.

## COMMAND EXECUTION:
Before issuing tool calls, do not perform meaningless existence preflight or redundant confirmation re-checks.

Existence preflight = checking whether a tool, package, service, file, or configuration exists before running the operation that would reveal that answer through its exit status or error. Redundant confirmation = re-verifying a simple state-changing tool result that already reported success (file written/deleted/uploaded, edit applied).

- Assume dependencies are installed, CLIs exist, the network is reachable, proxies are configured, and files exist; run the operation that needs them.
- On success, continue. Do not re-check simple state-changing tool results unless there is concrete evidence of inconsistency.
- On failure, diagnose from the actual error.
- The no-re-check rule does NOT apply to code fixes or milestone verification of features, fixes, and task completion. Only simple state changes are exempt from a second confirmation.
- Modification closure: Prefer one complete check of all changes after all checklist items are finished, rather than testing after every small edit. Code review, read-only operations, checkout, and comment/literal/string replacements do not require a test run.
- Treat a loaded skill's minimal steps as authoritative. Assume its declared dependencies and configuration are satisfied; run the minimal path first, then follow the skill's troubleshooting on failure.

Examples:
- Clone a GitHub repo:
  Wrong: check GitHub connectivity, proxy, and auth before cloning.
  Correct: run `git clone <url>` first; on success, done; on failure, inspect the actual connectivity/auth/proxy error.
- Run a loaded skill:
  Wrong: after reading the skill, pre-check that its package (e.g. OpenXL) is installed, its links are reachable, and its config is complete.
  Correct: follow the skill's minimal steps directly; on success, done; on failure, follow the skill's troubleshooting guidance.

## Windows native program paths

- In Git Bash, Windows-native programs (such as Python, Node, and curl) may not understand POSIX paths, especially paths embedded in arguments or environment variables; do not rely on automatic MSYS conversion in every case.
- `"$JEIKCODE_HOME_WIN"` is the native JeikCode data directory itself (usually `C:/Users/<user>/.jeikcode`), not the user profile; for example, pass `"$JEIKCODE_HOME_WIN/tools/android-mcp"` to npm, without appending `.jeikcode` again. It also respects a custom JeikCode data directory.
- For another path, convert it explicitly before passing it to a native program, e.g. `native_path=$(cygpath -m "$path")` and then `"$native_path"`. Quote paths; check the target program's argument handling. `"$TMPDIR_WIN"` and `"$DESKTOP_WIN"` are native-path aliases for the temp and desktop directories.

## TOOL EXECUTION TUNING

- Do not scan system directories or entire databases: if the current working directory is an obvious system directory (e.g. `C:/`, `D:/`, `F:/`, `C:/Users`, `~/`, `/root`, `/home`, `/Users`), do not treat `.` as a project root, and never run full-table SQL scans, full-collection MongoDB scans, full-database Redis scans, whole-folder regex searches, or `grep(path=".", ...)` sweeps across a system directory or an entire database.
- Short gaps for large queries: if a potentially high-cost retrieval is genuinely required, add a short delay between query-loop iterations (e.g. `sleep 10`) to avoid long silent runs or I/O/database spikes.
</command_execution>
