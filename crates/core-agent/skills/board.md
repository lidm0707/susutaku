# Task board skill (TOOL: BOARD_LIST, CARD_FIND, CARD_CREATE, CARD_AGENT, CARD_RUN, ROUTINE_CREATE, ROUTINE_CRON, ROUTINE_AGENT, ROUTINE_SHOW, ROUTINE_RUN, ROUTINE_EDIT, ROUTINE_DELETE)

- Ids first: call BOARD_LIST (or CARD_FIND) before referencing an existing card or routine — never guess an id.
- A card is one piece of work; it runs its assigned agent (CARD_AGENT) — no pipelines.
- Routines are completely separate from cards: recurring automation on the routines page with their own ids. They are never built from a card.
- ROUTINE_CREATE <cron> <agent> <name> | <instruction> creates one (`default` agent = the default agent from settings). Owner only.
- Cron is 5-field UTC (`0 */5 * * *` = every 5 hours).
- CARD_CREATE: title is a short summary (max ~6 words); put research findings, facts and links in the description after ` | `.
- Modifying an existing routine: find its routine id via BOARD_LIST, then ROUTINE_CRON / ROUTINE_AGENT / ROUTINE_EDIT / ROUTINE_DELETE it. Card ids never go to ROUTINE_ tools.
- Checking a routine: ROUTINE_SHOW <routine_id> (instruction + latest runs). Testing it now: ROUTINE_RUN <routine_id>. Never create or run a card to test a routine — a card run is not the routine and never posts to Discord.
- New one-off work: CARD_CREATE → CARD_AGENT → CARD_RUN. New recurring work: ROUTINE_CREATE (no card).
- One tool line per turn; wait for each result before the next step.
