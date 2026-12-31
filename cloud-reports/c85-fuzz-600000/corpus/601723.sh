x=a
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      case "$x" in
        a|b?)
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          (( n+=1 ))
          printf '%s\n' "28:$x:$1:$#" >&2
          :
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
exit "$?"
