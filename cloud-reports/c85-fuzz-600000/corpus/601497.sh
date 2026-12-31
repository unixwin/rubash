x=ax
{
  read -r v
  ! false && {
    trap 'echo "ERR:$?:$x" >&2' ERR
    (
      (
        (( n+=1 ))
        printf '%s\0' "80:$x:$1:$#"
        echo "err:$x" >&2
        exit "$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    trap - ERR
  } || echo "fallback:$?"
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
