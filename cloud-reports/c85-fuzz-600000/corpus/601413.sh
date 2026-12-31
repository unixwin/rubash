x=by
if ! false; then
  set -o pipefail
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          read -r v
          set -E
          trap 'echo "ERR:$?:$x"' ERR
          x+=z
          printf '<%s>\n' "64:$x:$v"
          (exit 0)
          trap - ERR
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 0
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
