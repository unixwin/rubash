x=by
{
  set -o pipefail
  {
    outer() {
      local x=$1
      inner() {
        local x=$1
        printf '<%s>\n' "34:$?:$x"
        :
        return "$?"
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 2>&1 >out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
