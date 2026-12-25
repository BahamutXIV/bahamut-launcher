#include "menu_icons.h"

#include "game_element.h"
#include "xhbar_slots.h"

#include <array>

namespace
{

struct MenuIcon
{
    const char* name;
    const char* icon; // The number of one of the client's icons.
};

// The icons added left of the client's main menu, from left to right.
// Each one is updated by its name with UpdateMenuIcon.
constexpr std::array kMenuIcons{
    MenuIcon{ "Sprint", "10022" }, // A running character.
};

std::string IconLayout(const MenuIcon& icon)
{
    const std::string name = icon.name;
    return "<Grid Margin=\"0,0,14,10\" VerticalAlignment=\"Bottom\">"
           "<Button Template=\"{StaticResource ControlTemplate_Button_CraftGatheringIcon}\" SqwtStyle=\"BTN_null\" Name=\"Button_" +
           name + "\" SqwtDesignData.StringValue0=\"" + icon.icon +
           "\" Help.Type=\"1\" />"
           // As the client's clock, but larger.
           "<TextBlock FontSize=\"14\" FontStyle=\"Italic\" FontEdge=\"True\" SqwtStyle=\"TBL_null\" Name=\"TextBlock_" +
           name + "\" HorizontalAlignment=\"Center\" VerticalAlignment=\"Center\" IsHitTestVisible=\"False\" /></Grid>";
}

std::uint32_t FindElement(std::uint32_t mainModule, const std::string& name)
{
    return bahamut_client::xhbar::FindNamedElement(mainModule, name, &ReadClient, nullptr);
}

} // namespace

std::string AddMenuIcons(std::string_view layout)
{
    // The icons go left of the tray's rows, in a stack with the client's crafting icon.
    const auto crafting = layout.find("<Button Command=\"UILuaCommands.Operate\" Template=\"{StaticResource ControlTemplate_Button_CraftGatheringIcon}\"");
    const auto end      = layout.find("/>", crafting);
    if (crafting == std::string_view::npos || end == std::string_view::npos)
    {
        return {};
    }
    std::string icons = "<StackPanel Orientation=\"Horizontal\" SqwtStyle=\"NULL\" VerticalAlignment=\"Bottom\" IsHitTestVisible=\"False\" Grid.RowSpan=\"4\">";
    for (const MenuIcon& icon : kMenuIcons)
    {
        icons += IconLayout(icon);
    }
    std::string changed(layout);
    changed.insert(end + 2, "</StackPanel>");
    changed.insert(crafting, icons);
    return changed;
}

bool UpdateMenuIcon(std::uint32_t mainModule, const std::string& name, const char* text, const char* opacity, const char* help)
{
    // Searched on each use, because the client can close its icon tray.
    const std::uint32_t button = FindElement(mainModule, "Button_" + name);
    const std::uint32_t label  = FindElement(mainModule, "TextBlock_" + name);
    if (button == 0 || label == 0)
    {
        return false;
    }
    SetElementProperty(label, "Text", text);
    SetElementProperty(button, "VisualOpacity", opacity);
    const bool hovered = IsElementProperty(button, "IsMouseOver");
    // The client fills its help window from numbered texts only, and leaves it as it was for an icon without one.
    if (const std::uint32_t tip = hovered ? FindElement(mainModule, "TextBlock_HelpType_1") : 0; tip != 0)
    {
        SetElementProperty(tip, "Text", help);
    }
    return hovered;
}
