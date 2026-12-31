x=a
trap 'echo "DEBUG:$?:$x"' DEBUG
{
  read -r v
  (( $# == 0 )) && {
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x" in
          [ab]*)
            printf '<%s>\n' "99:$x"
            (exit 3)
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  } || echo "fallback:$?"
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
trap - DEBUG
