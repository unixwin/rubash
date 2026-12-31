trap 'echo parent' EXIT
( trap - EXIT; echo child; exit 3 )
exit 9
