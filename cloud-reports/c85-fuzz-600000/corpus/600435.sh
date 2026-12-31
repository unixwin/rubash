x=b
{
  read -r v
  trap 'echo "EXIT:$?:$x"' EXIT
  (
    set -m
    (
      case "$x" in
        [ab]*)
          printf '%s\n' "53:$x:$v" >&2
          (exit 5)
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
