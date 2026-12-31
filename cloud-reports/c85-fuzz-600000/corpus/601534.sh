x=ax
(
  (
    v=$(
      trap 'echo "EXIT:$?:$x"' EXIT
      {
        printf '<%s>\n' "21:$x"
        (( n % 2 ))
      } &>out
      echo "fd:$?"
      cat out
    )
    echo "sub:$?:$v"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
