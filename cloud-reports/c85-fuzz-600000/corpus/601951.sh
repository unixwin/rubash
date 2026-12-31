x=by
if (( $# == 0 )); then
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          for ((i=1;i<=2;i++)); do
            for j in a b; do
              echo "iter:$?:$i"
              printf '<%s>\n' "27:$?:$x" >&2
              :
              if [[ $x = b* ]]; then continue 2; fi
            done
          done
        } 2>out
        echo "fd:$?"
        cat out
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
