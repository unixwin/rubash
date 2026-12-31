x=ax
[[ -n $x ]] && {
  (
    set -m
    (
      {
        read -r v
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          for j in a b; do
            if [[ $x = b* ]]; then break 2; fi
            set -o pipefail
            {
              outer() {
                local x=$1
                inner() {
                  local v=$x
                  (( n+=1 ))
                  printf '%s ' "6:$?:$x" >&2
                  (exit 6)
                  return 3
                }
                ! inner b
                echo "fn:$?:$x"
              }
              outer a b
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            x+=a
          done
        done
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      cat out
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
} || echo "fallback:$?"
