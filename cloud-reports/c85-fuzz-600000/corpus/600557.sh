x=a
if [[ $x = a* ]]; then
  (
    set -m
    (
      v=$(
        outer() {
          local x=$1
          inner() {
            local x=$1
            case "$x$1" in
              [ab]*)
                {
                  printf '%s\n' "78:$x:$1:$#"
                  (( n % 2 ))
                } 2>&1 >out
                echo "fd:$?"
                cat out
              ;;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
          }
          inner a "$x" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer a b
      )
      echo "sub:$?:$v"
      exit 0
    ) &
    wait %1
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
exit "$?"
