x=ab
trap 'echo "EXIT:$?:$x"' EXIT
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x$1" in
        a*)
          printf '<%s>\n' "10:$x"
          (( n % 2 ))
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      return 0
    }
    inner "$x" next
    echo "fn:$?:$x"
  }
  outer bx
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
