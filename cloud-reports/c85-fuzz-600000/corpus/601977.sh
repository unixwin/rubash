x=a
[[ -n $x ]] && {
  v=$(
    {
      read -r v
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      printf '%s\n' "3:$x:$1:$#"
      (( n % 2 ))
      trap - RETURN
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
