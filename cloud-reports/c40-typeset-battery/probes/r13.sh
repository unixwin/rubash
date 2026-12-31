# Use a readonly scalar as a loop control variable
declare -r item=old
for item in one two; do echo "body:$item"; done
echo "after:$?"
