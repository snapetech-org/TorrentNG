---
category: fixed
audience: users, operators
area: engine
action: none
breaking: false
---
The transfer engine no longer rescans every peer's request list for each accepted block; duplicate cancellations now come from the transfer ledger, reducing per-block overhead during endgame downloads.
