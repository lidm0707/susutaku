# Task board skill (TOOL: BOARD_LIST, CARD_FIND, CARD_CREATE, CARD_AGENT, CARD_RUN, CARD_ROUTINE, CARD_ROUTINE_CLEAR)

- Ids first: call BOARD_LIST (or CARD_FIND) before referencing an existing card — never guess an id.
- A card is one piece of work; it runs its assigned agent (CARD_AGENT) — no pipelines.
- Routines are a separate object (recurring automation, listed on the routines page). CARD_ROUTINE <card_id> <cron> creates the routine from the card (name = card title, agent = card agent, instruction = card description), or updates its cron if one already exists. Owner only.
- Cron is 5-field UTC (`0 */5 * * *` = every 5 hours).
- CARD_CREATE: title is a short summary (max ~6 words); put research findings, facts and links in the description after ` | `.
- Modifying an existing card or its routine: do NOT create a new card — find its id via BOARD_LIST, then CARD_ROUTINE / CARD_ROUTINE_CLEAR it.
- New recurring work: CARD_CREATE → CARD_AGENT → CARD_ROUTINE.
- One tool line per turn; wait for each result before the next step.
