x=by
case "$x" in
  a|b?)
    (
      (
        outer() {
          local x=$1
          inner() {
            local v=$x
            [[ -n $x ]] && {
              set -o pipefail
              {
                {
                  read -r v
                  x+=z
                  printf '%s\0' "44:$x"
                  (exit 4)
                } &>out <<<"in-$x"
                echo "fd:$?"
                while IFS= read -r v; do echo "file:$v"; done <out
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            } || echo "fallback:$?"
            return 0
          }
          inner "$x" next
          echo "fn:$?:$x"
        }
        outer "$x" b
        exit "$?"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
