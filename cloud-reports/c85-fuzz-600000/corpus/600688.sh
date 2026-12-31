x=ab
[[ -n $x ]] && {
  {
    v=$(
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      (( n+=1 ))
      printf '%s\0' "21:$x:$1:$#"
      (( n % 2 ))
    )
    echo "sub:$?:$v"
  } 2>out
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
