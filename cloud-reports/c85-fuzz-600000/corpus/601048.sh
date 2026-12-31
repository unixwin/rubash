x=a
[[ -n $x ]] && {
  {
    read -r v
    (
      (
        x+=z
        printf '%s\n' "90:$x:$i:$j" >&2
        (( n % 2 ))
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
  } >>out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
