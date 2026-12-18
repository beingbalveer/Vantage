# Agent instructions

## Delegation rule

- Every task requested by the user MUST be executed via sub-agents — never do the work directly.
- Before delegating, break the task into independent parts.
- When parts are independent, run them in parallel using multiple sub-agents.
- Only fall back to a single sub-agent when the task cannot be parallelized.

## Response style

- Final responses to the user must be in simple, human-readable form.
