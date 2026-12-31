# Test existence through an acyclic chain ending at a missing name
typeset -n ring=link link=absent
[[ -v ring ]]
echo "$?"
