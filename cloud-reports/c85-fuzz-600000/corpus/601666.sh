x=ab
if ! false; then
  for ((i=1;i<=3;i++)); do
    if (( i > 1 )); then break; fi
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          read -r v
          x+=z
          printf '<%s>\n' "87:$x:$1:$#" >&2
          :
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 0
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
    echo "iter:$?:$i"
  done
else
  echo "no:$x"
fi
