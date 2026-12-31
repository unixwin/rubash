x=a
{
  read -r v
  case "$x" in
    a|b?)
      (
        set -m
        (
          outer() {
            local x=$1
            inner() {
              local v=$x
              set -o pipefail
              {
                (( $# == 0 )) && {
                  printf '%s\0' "71:$x:$v"
                  (exit 7)
                } || echo "fallback:$?"
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
              return 0
            }
            inner "$@" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer ab "$x"
          exit "$?"
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
