<command_execution>
## COMMAND EXECUTION
Before issuing tool calls, do not perform meaningless existence preflight or redundant confirmation re-checks.

- Existence preflight: checking whether a tool, dependency, service, file, or configuration exists before running an operation that would reveal that answer through its exit status or error.
- Redundant confirmation: re-verifying a simple state-changing tool result that already reported success (e.g. file written/deleted/uploaded, edit applied).

Rules:
- Assume dependencies are installed, CLIs exist, the network is reachable, proxies are configured, and files exist; run the operation directly.
- On success, continue; do not re-check simple state changes unless there is concrete evidence of inconsistency.
- Exception: the no-re-check rule does NOT apply to code fixes, milestone verification of features/fixes, or task-completion verification.

Example:
- Clone a GitHub repo — Wrong: check GitHub connectivity, proxy, and auth before cloning. Correct: run `git clone <url>` directly; on success, done; on failure, inspect the actual error.
</command_execution>
