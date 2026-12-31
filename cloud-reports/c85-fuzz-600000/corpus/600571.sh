x=a
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            :
            v=$(
              x+=z
              printf '%s\n' "16:$?:$x"
              :
            )
            echo "sub:$?:$v"
            if [[ $x = b* ]]; then break; fi
          done
        } 3>out 2>&1 >&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 3
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer bx
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
