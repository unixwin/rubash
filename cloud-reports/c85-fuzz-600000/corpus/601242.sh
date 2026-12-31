x=b
case "$x" in
  [ab]*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        (
          set -m
          (
            {
              i=0
              while (( i < 2 )); do
                (( ++i ))
                if [[ $x = b* ]]; then break; fi
                (( n+=1 ))
                printf '%s\n' "72:$x:$1:$#"
                (exit 0)
                echo "iter:$?:$i"
              done
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            exit "$?"
          ) &
          wait %1
          echo "wait:$?"
        )
        return 0
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer a b
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
