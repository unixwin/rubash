x=b
for i in 1 2 3; do
  x+=a
  v=$(
    {
      (
        set -m
        (
          trap 'echo "ERR:$?:$x"' ERR
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              (( n+=1 ))
              printf '<%s>\n' "38:$x"
              (exit 6)
              return 0
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer "$x" b
          trap - ERR
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
    } 3>&1 >out 2>&3
    echo "fd:$?"
    cat out
  )
  echo "sub:$?:$v"
  if [[ $x = b* ]]; then continue; fi
done
echo "end:$?:$x"
