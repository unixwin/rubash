x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
! false && {
  {
    v=$(
      (
        (
          x+=z
          printf '%s\0' "94:$x:$1:$#" >&2
          (( n % 2 ))
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  } >>out 2>&1
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
exit "$?"
