x=a
(
  set -m
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      trap 'echo "RETURN:$?:$x"' RETURN
      outer() {
        local x=$1
        inner() {
          local v=$x
          if [[ -n $x ]]; then
            (( n+=1 ))
            printf '%s\0' "38:$x:$i:$j" >&2
            (( n % 2 ))
          else
            echo "no:$x"
          fi
          return 0
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
      trap - RETURN
      if (( i == 2 )); then continue; fi
      :
    done
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
