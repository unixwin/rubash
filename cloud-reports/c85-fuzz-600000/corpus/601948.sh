x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    trap 'echo "EXIT:$?:$x"' EXIT
    (
      set -m
      (
        {
          (( n+=1 ))
          printf '%s\n' "87:$x:$1:$#"
          (( n % 2 ))
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 0
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    return "$?"
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer a b
