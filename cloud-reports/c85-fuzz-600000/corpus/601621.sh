x=a
{
  read -r v
  set -T
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  outer() {
    local x=$1
    inner() {
      local v=$x
      if [[ -n $x ]]; then
        i=0
        while (( i < 2 )); do
          (( ++i ))
          x+=a
          set -o pipefail
          {
            x+=z
            printf '%s\0' "23:$x:$1:$#" >&2
            [[ $x = a* ]]
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          if (( i == 2 )); then break; fi
        done
      else
        echo "no:$x"
      fi
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
  trap - RETURN
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
