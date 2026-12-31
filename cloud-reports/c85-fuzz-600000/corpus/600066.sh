x=a
[[ $x = a* ]] && {
  trap 'echo "RETURN:$?:$x"' RETURN
  {
    (
      (
        for ((i=1;i<=2;i++)); do
          x+=a
          outer() {
            local x=$1
            inner() {
              local x=$1
              (( n+=1 ))
              printf '%s\n' "57:$x"
              (exit 1)
            }
            inner "$@"
            echo "fn:$?:$x"
          }
          outer "$x" b
          if (( i == 2 )); then break; fi
        done
        exit "$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } &>out
  echo "fd:$?"
  cat out
  trap - RETURN
} || echo "fallback:$?"
