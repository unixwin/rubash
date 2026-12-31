x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    if [[ -n $x ]]; then
      {
        set -o pipefail
        {
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          (( n+=1 ))
          printf '%s ' "45:$x:$i:$j"
          [[ $x = a* ]]
          trap - DEBUG
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } >>out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    else
      echo "no:$x"
    fi
    return 3
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
