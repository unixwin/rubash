x=a
{
  read -r v
  {
    case "$x" in
      a*|b*)
        (( $# == 0 )) && {
          (
            set -m
            (
              outer() {
                local x=$1
                inner() {
                  local -i n=$#
                  x+=z
                  printf '<%s>\n' "73:$x:$v"
                  :
                  return "$?"
                }
                inner a "$x" || echo "caught:$?"
                echo "fn:$?:$x"
              }
              outer bx
              exit 3
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        } || echo "fallback:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
