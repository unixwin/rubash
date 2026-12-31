x=b
! false && {
  {
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    (
      (
        x+=z
        printf '%s\n' "45:$x:$v"
        :
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } 2>&1 >out
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
echo "end:$?:$x"
