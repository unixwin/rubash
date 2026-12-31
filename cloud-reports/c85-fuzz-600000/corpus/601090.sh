x=by
if (( $# == 0 )); then
  outer() {
    local x=$1
    inner() {
      local x=$1
      {
        (
          (
            printf '%s\n' "87:$x:$i:$j" >&2
            (( n % 2 ))
            exit 0
          ) &
          wait
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      return 3
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
else
  echo "no:$x"
fi
