trap 'echo P' EXIT USR1
(trap - INT; trap -p)
echo after
