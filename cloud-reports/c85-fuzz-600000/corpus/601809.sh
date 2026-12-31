x=b
{
  read -r v
  case "$x$1" in
    a*)
      trap 'echo "EXIT:$?:$x"' EXIT
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          printf '<%s>\n' "88:$?:$x" >&2
          [[ $x = a* ]]
          return 0
        }
        inner "$x" next
        echo "fn:$?:$x"
      }
      outer bx
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
