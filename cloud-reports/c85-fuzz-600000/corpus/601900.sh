x=by
(
  (
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          for i in 1 2 3; do
            if [[ $x = b* ]]; then break; fi
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            (( n+=1 ))
            printf '%s\0' "8:$x:$1:$#" >&2
            [[ $x = a* ]]
            trap - DEBUG
            x+=a
          done
        } 2>out
        echo "fd:$?"
        cat out
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
