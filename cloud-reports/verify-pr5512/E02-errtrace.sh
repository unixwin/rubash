trap '' ERR
(trap -p ERR; trap - INT; echo after; trap -p ERR)
set -E
(trap - INT; echo traced; trap -p ERR)
