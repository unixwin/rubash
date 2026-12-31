x=by
{
  [[ -n $x ]] && {
    set -o pipefail
    {
      for i in 1 2 3; do
        printf '%s\0' "96:$x:$1:$#"
        false
        if (( i > 1 )); then break; fi
        x+=a
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } || echo "fallback:$?"
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
exit "$?"
