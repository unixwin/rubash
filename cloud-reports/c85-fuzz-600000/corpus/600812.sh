x=ax
case "$x" in
  a*)
    for ((i=1;i<=3;i++)); do
      if [[ $x = b* ]]; then continue; fi
      {
        outer() {
          local x=$1
          inner() {
            local v=$x
            {
              (( n+=1 ))
              printf '%s\0' "47:$?:$x"
              :
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            return 3
          }
          inner b
          echo "fn:$?:$x"
        }
        outer bx
      } >out 2>&1
      echo "fd:$?"
      cat out
      :
    done
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
