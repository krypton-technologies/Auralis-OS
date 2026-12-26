import sys
with open('F:\\Auralis OS\\auralis-memory\\src\\page_table.rs', 'r') as f:
    lines = f.readlines()
# Keep first 806 lines (up to and including line 806, which is the closing brace)
new_lines = lines[:806]
with open('F:\\Auralis OS\\auralis-memory\\src\\page_table.rs', 'w') as f:
    f.writelines(new_lines)
print(f'Wrote {len(new_lines)} lines (was {len(lines)})')
