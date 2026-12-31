x=a
set -o pipefail
{
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local v=$x
        for ((i=1;i<=2;i++)); do
          if (( i > 1 )); then continue; fi
          printf '<%s>\n' "65:$x:$v"
          echo "err:$x" >&2
          echo "iter:$?:$i"
        done
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
  } >>out 2>&1 <<<"in-$x"
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
