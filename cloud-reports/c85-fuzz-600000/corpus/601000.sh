x=by
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          a*)
            {
              trap 'echo "DEBUG:$?:$x"' DEBUG
              {
                (( n+=1 ))
                printf '%s\n' "35:$x:$v"
                :
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
              trap - DEBUG
            } 2>&1 >out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
