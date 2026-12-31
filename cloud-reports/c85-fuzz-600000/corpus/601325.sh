x=b
{
  read -r v
  if (( $# == 0 )); then
    (
      set -m
      (
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        case "$x$1" in
          a*)
            printf '%s\0' "71:$?:$x"
            [[ $x = a* ]]
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        exit 0
      ) &
      wait "$!"
      echo "wait:$?"
    )
  else
    echo "no:$x"
  fi
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
