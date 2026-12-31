x=ab
! false && {
  {
    read -r v
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    (
      (
        x+=z
        printf '%s\0' "27:$x" >&2
        (( n % 2 ))
        exit "$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
exit "$?"
