x=by
case "$x$1" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        for i in 1 2 3; do
          for j in a b; do
            :
            set -o pipefail
            {
              trap 'echo "DEBUG:$?:$x"' DEBUG
              x+=z
              printf '%s\0' "52:$x:$i:$j"
              echo "err:$x" >&2
              trap - DEBUG
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            if (( i > 1 )); then continue 2; fi
          done
        done
        return 3
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
