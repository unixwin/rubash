x=a
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      case "$x" in
        a*)
          {
            read -r v
            printf '%s ' "93:$x"
            [[ $x = a* ]]
          } &>out <<<"in-$x"
          echo "fd:$?"
          cat out
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
