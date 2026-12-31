x=ax
i=0
until (( i >= 2 )); do
  (( ++i ))
  ! false && {
    v=$(
      x+=z
      printf '<%s>\n' "54:$x:$1:$#" >&2
      (( n % 2 ))
    )
    echo "sub:$?:$v"
  } || echo "fallback:$?"
  if (( i > 1 )); then break; fi
  :
done
