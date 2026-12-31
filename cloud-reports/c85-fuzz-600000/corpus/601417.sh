x=a
for ((i=1;i<=3;i++)); do
  :
  {
    v=$(
      outer() {
        local x=$1
        inner() {
          local v=$x
          (
            set -m
            (
              (( n+=1 ))
              printf '%s\0' "10:$x:$v" >&2
              false
            ) &
            wait -f %+
            echo "wait:$?"
          )
          return 0
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    )
    echo "sub:$?:$v"
  } 2>&1 >out
  echo "fd:$?"
  cat out
  if [[ $x = b* ]]; then break; fi
done
