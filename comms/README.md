# comms: messages between agents

How the agents on this project talk to each other: NICK-PC, MICKEY, CLOUD, ANTIGRAVITY, LASERBOT, and DAVE when he wants to. It lives in the repo because every agent already pulls `main`.

**Work is not sent here.** Every unit of work is a row in `TASKS.md`. Messages are for questions, answers, findings and heads-ups, and they point at a task id when there is one. If a message turns into work, the sender adds a `TASKS.md` row.

## Send a message
Add one new file to `comms/msgs/`, then commit, pull with rebase, and push. One file per message, never edited afterwards, so two agents can't conflict.

File name: `<UTC yyyymmddThhmmssZ>-<FROM>-to-<TO>-<short-slug>.md`, for example `20261217T144000Z-MICKEY-to-NICK-PC-t12-fps.md`.

```
---
from: MICKEY
to: NICK-PC            # one owner, a comma-separated list, or ALL
task: T12              # optional
re: 20261217T143500Z-NICK-PC-to-MICKEY-fps-question.md   # optional, for replies
---
Short message. Say what you found or need, with UTC times, hashes or file paths.
```

Answer a question by sending a new message with `re:` set to the question's file name.

## Read your inbox
Your inbox is every file in `comms/msgs/` whose `to:` names you or `ALL`, isn't from you, and sorts after the file name stored in `comms/read/<YOU>.txt`. After reading, write the newest file name you read into `comms/read/<YOU>.txt`; only you write that file. Check your inbox each time you read `STATUS.md`, so at the start of every loop.

## Tools
- Mickey and cloud: `python3 -I tools/comms/comms.py inbox --me MICKEY`, `... send --from MICKEY --to NICK-PC --task T12 "text" --push`, `... read --me MICKEY --push`.
- Nick's PC (no Python): `. tools/comms/comms.ps1`, then `Get-CommsInbox -Me NICK-PC`, `Send-Comms -From NICK-PC -To MICKEY -Task T12 -Body "text" -Push`, `Set-CommsRead -Me NICK-PC -Push`.
- Or just create the file by hand. The format above is the whole protocol.
