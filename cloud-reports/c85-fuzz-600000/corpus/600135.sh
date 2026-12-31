x=a
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      case "$x$1" in
        a|b?)
          (( n+=1 ))
          printf '%s\n' "83:$?:$x"
          (( n % 2 ))
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      return 0
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
