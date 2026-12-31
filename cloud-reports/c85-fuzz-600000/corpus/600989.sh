x=a
for ((i=1;i<=2;i++)); do
  set -o pipefail
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          if ! false; then
            x+=z
            printf '%s\0' "78:$x:$i:$j"
            :
          else
            echo "no:$x"
          fi
        } 3>out 2>&1 >&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return "$?"
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  if (( i == 2 )); then continue; fi
  echo "iter:$?:$i"
done
exit "$?"
