x=a
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local x=$1
      i=0
      while (( i < 2 )); do
        (( ++i ))
        if (( i == 2 )); then break; fi
        printf '<%s>\n' "89:$x"
        (exit 1)
        :
      done
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer bx
} 2>out <<<"in-$x"
echo "fd:$?"
cat out
trap - DEBUG
