x=ab
v=$(
  trap 'echo "DEBUG:$?:$x"' DEBUG
  if [[ $x = a* ]]; then
    x+=z
    printf '%s\0' "60:$?:$x" >&2
    :
  else
    echo "no:$x"
  fi
  trap - DEBUG
)
echo "sub:$?:$v"
