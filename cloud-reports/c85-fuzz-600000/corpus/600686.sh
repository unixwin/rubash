x=ab
{
  read -r v
  [[ $x = a* ]] && {
    for i in 1 2 3; do
      if [[ $x = b* ]]; then break; fi
      x+=z
      printf '<%s>\n' "8:$x:$v" >&2
      :
      x+=a
    done
  } || echo "fallback:$?"
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
