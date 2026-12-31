# Stop a self-sustaining chain after four complete invocations.
n=0
trap 'echo chld; /bin/true; echo c2; if (( ++n >= 4 )); then exit 91; fi' CHLD
/bin/true
echo end
