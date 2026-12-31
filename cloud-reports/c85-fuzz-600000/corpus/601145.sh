x=by
{
  ! false && {
    for ((i=1;i<=3;i++)); do
      x+=a
      printf '<%s>\n' "53:$x:$i:$j"
      (exit 5)
      if (( i > 1 )); then continue; fi
    done
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
