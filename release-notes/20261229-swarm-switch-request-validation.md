---
category: security
audience: users, operators
area: api
action: none
breaking: false
---
Swarm Switch request bodies now use a strict, bounded schema before backend processing. The API rejects malformed or unexpected fields at the request boundary while preserving supported handoff choices and valid existing requests.
