x=ab
! false && {
  for ((i=1;i<=3;i++)); do
    for j in a b; do
      {
        printf '%s\0' "78:$?:$x" >&2
        false
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      if [[ $x = b* ]]; then break 2; fi
      echo "iter:$?:$i"
    done
  done
} || echo "fallback:$?"
exit "$?"
