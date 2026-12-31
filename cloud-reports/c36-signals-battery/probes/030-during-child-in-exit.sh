trap 'echo reaped' CHLD
trap '/usr/bin/true; echo shutdown' EXIT
exit 7
