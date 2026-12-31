x=ax
for ((i=1;i<=3;i++)); do
  :
  outer() {
    local x=$1
    inner() {
      local x=$1
      set -o pipefail
      {
        {
          read -r v
          x+=z
          printf '%s ' "56:$?:$x"
          (exit 0)
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      return "$?"
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
  if [[ $x = b* ]]; then break; fi
done
exit "$?"
