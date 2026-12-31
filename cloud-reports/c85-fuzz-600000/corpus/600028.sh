x=b
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
case "$x$i" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        ! false && {
          set -o pipefail
          {
            (
              (
                (( n+=1 ))
                printf '<%s>\n' "74:$?:$x" >&2
                (( n % 2 ))
              ) &
              wait
              echo "wait:$?"
            )
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } || echo "fallback:$?"
        return 0
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - DEBUG
