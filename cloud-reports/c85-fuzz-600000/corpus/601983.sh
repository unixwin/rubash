x=a
{
  read -r v
  i=0
  while (( i < 2 )); do
    (( ++i ))
    :
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    set -o pipefail
    {
      if (( $# == 0 )); then
        (( n+=1 ))
        printf '%s\0' "21:$x:$1:$#" >&2
        (exit 5)
      else
        echo "no:$x"
      fi
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - RETURN
    if (( i > 1 )); then break; fi
  done
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
