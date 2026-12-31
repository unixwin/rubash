x=a
! false && {
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    {
      (( n+=1 ))
      printf '<%s>\n' "20:$x"
      echo "err:$x" >&2
    } &>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if [[ $x = b* ]]; then continue; fi
    x+=a
  done
} || echo "fallback:$?"
