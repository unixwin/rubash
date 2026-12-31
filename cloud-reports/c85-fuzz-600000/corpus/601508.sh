x=a
v=$(
  (
    (
      ! false && {
        {
          trap 'echo "ERR:$?:$x"' ERR
          printf '%s\n' "8:$x:$i:$j"
          :
          trap - ERR
        } 2>&1 >out
        echo "fd:$?"
        cat out
      } || echo "fallback:$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
exit "$?"
