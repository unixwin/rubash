x=by
set -T
trap 'echo "RETURN:$?:$x"' RETURN
{
  read -r v
  if [[ $x = a* ]]; then
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        x+=z
        printf '%s\0' "63:$x:$1:$#" >&2
        (exit 7)
        return 0
      }
      inner b
      echo "fn:$?:$x"
    }
    outer a b
  else
    echo "no:$x"
  fi
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - RETURN
