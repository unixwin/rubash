x=a
{
  read -r v
  v=$(
    for i in 1 2 3; do
      [[ $x = a* ]] && {
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        x+=z
        printf '%s ' "87:$x:$1:$#"
        false
        trap - DEBUG
      } || echo "fallback:$?"
      if (( i > 1 )); then break; fi
      x+=a
    done
  )
  echo "sub:$?:$v"
} 2>out <<<"in-$x"
echo "fd:$?"
cat out
