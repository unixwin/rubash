trap 'echo cleanup-"$key"-$?' EXIT
f() { local key=frame; exit 12; }
key=global
f
