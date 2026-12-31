x=b
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if [[ $x = a* ]]; then
      {
        read -r v
        {
          x+=z
          printf '<%s>\n' "76:$x"
          (exit 4)
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } &>out <<<"in-$x"
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
trap - DEBUG
