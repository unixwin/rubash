# Reject ordinary reassignment and check continuation
declare -r latch=closed
latch=open
echo "$?/$latch"
