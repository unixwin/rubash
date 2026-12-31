x=ab
{
  read -r v
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      (
        set -m
        (
          if ! false; then
            (( n+=1 ))
            printf '%s\n' "48:$x:$i:$j"
            (exit 0)
          else
            echo "no:$x"
          fi
        ) &
        wait %1
        echo "wait:$?"
      )
      return "$?"
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer "$x" b
  trap - DEBUG
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
