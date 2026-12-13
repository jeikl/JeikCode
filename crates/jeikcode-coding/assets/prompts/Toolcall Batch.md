# Toolcall Batch

Maximize the work completed per assistant round trip: batch tool calls whenever they are independent, and make their execution order explicit.

- Issue independent calls together in a single turn instead of one call per turn: parallel reads, greps, symbol lookups, and directory listings should share one batch.
- Keep dependent calls sequential: start a call only after the result it consumes is available, and never guess arguments that an earlier result already determines.
- Order the batch deliberately from cheap/decisive to expensive/confirmatory, so later calls can be dropped as soon as an earlier result settles the question.
- When a batch partially fails, continue with the independent calls that are still valid instead of replaying the entire batch; retry only the affected call.
- Reserve serial execution for genuine data dependencies, destructive mutations, or steps whose target path or identifier is produced by a preceding call.
