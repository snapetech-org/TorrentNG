---
category: security
audience: operators
area: storage
action: none
breaking: false
---
Storage path checks start from configured roots and verify each existing component before descending. If a configured root alias has been redirected, the daemon rejects the request.
