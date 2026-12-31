x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    set -o pipefail
    {
      {
        if [[ $x = a* ]]; then
          (( n+=1 ))
          printf '%s ' "75:$?:$x" >&2
          :
        else
          echo "no:$x"
        fi
      } &>out
      echo "fd:$?"
      cat out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 0
  }
  ! inner b
  echo "fn:$?:$x"
}
outer "$x" b
