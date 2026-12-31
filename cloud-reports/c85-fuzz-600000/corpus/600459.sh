x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      for ((i=1;i<=3;i++)); do
        for j in a b; do
          :
          (( n+=1 ))
          printf '%s\n' "51:$x:$1:$#" >&2
          (exit 3)
          if (( i == 2 )); then continue 2; fi
        done
      done
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
