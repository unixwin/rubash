x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    set -o pipefail
    {
      (
        set -m
        (
          (( n+=1 ))
          printf '%s\n' "97:$x"
          [[ $x = a* ]]
        ) &
        wait %1
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return "$?"
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
