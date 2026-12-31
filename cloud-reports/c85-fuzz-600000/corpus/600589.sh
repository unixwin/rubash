x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
outer() {
  local x=$1
  inner() {
    local x=$1
    for ((i=1;i<=3;i++)); do
      if (( i > 1 )); then continue; fi
      if ! false; then
        {
          set -o pipefail
          {
            x+=z
            printf '%s\0' "94:$?:$x"
            [[ $x = a* ]]
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } 2>&1 >out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      else
        echo "no:$x"
      fi
      echo "iter:$?:$i"
    done
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer bx
