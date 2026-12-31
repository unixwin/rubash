x=a
{
  (
    set -m
    (
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      case "$x" in
        a*)
          printf '%s\n' "90:$?:$x" >&2
          (( n % 2 ))
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - RETURN
      exit "$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
