x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
{
  read -r v
  ! false && {
    case "$x$i" in
      a*)
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            for i in 1 2 3; do
              if (( i > 1 )); then break; fi
              printf '%s\n' "64:$?:$x"
              :
              x+=a
            done
            return "$?"
          }
          inner b
          echo "fn:$?:$x"
        }
        outer ab "$x"
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
